package fr.privahost.privanas;

import java.awt.Desktop;
import java.io.BufferedReader;
import java.io.File;
import java.io.InputStreamReader;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.concurrent.TimeUnit;
import javax.swing.JOptionPane;
import javax.swing.UIManager;

/**
 * Point d'entrée du .jar, compilé pour Java 8 (les autres classes visent Java 11).
 *
 * Sous Windows, le double-clic sur un .jar lance souvent le vieux Java 8 de java.com même
 * quand un Java récent est installé : on obtenait alors « A Java Exception has occurred ».
 * Ce lanceur démarre l'appli directement avec Java 11+, sinon cherche le Java le plus récent
 * de l'ordinateur et relance le .jar avec lui ; s'il n'y en a aucun, il explique quoi installer.
 */
public final class Launcher {
    private static final int MIN = 11;
    private static final String RELAUNCHED = "privanas.relance";

    private Launcher() {
    }

    public static void main(String[] args) throws Exception {
        if (major(System.getProperty("java.specification.version", "1.8")) >= MIN) {
            // Pas de référence directe : Java 8 ne doit jamais charger les classes Java 11.
            Class.forName("fr.privahost.privanas.PrivaNASApp").getMethod("main", String[].class).invoke(null, (Object) args);
            return;
        }
        File jar = selfJar();
        if (jar != null && System.getProperty(RELAUNCHED) == null) {
            File java = bestJava();
            if (java != null) {
                List<String> cmd = new ArrayList<String>();
                cmd.add(java.getPath());
                cmd.add("-D" + RELAUNCHED + "=1");
                cmd.add("-jar");
                cmd.add(jar.getPath());
                for (String a : args) cmd.add(a);
                new ProcessBuilder(cmd).inheritIO().start();
                return;
            }
        }
        tooOld();
    }

    /** "1.8" → 8, "11" → 11, "17.0.12" → 17, "1.8.0_513" → 8. */
    static int major(String v) {
        if (v == null) return 0;
        v = v.trim().replace("\"", "");
        if (v.startsWith("1.")) v = v.substring(2);
        int end = 0;
        while (end < v.length() && Character.isDigit(v.charAt(end))) end++;
        try {
            return end == 0 ? 0 : Integer.parseInt(v.substring(0, end));
        } catch (NumberFormatException e) {
            return 0;
        }
    }

    private static File selfJar() {
        try {
            File f = new File(Launcher.class.getProtectionDomain().getCodeSource().getLocation().toURI());
            return f.isFile() ? f : null;
        } catch (Exception e) {
            return null;
        }
    }

    private static boolean windows() {
        return System.getProperty("os.name", "").toLowerCase(Locale.ROOT).contains("win");
    }

    private static boolean mac() {
        return System.getProperty("os.name", "").toLowerCase(Locale.ROOT).contains("mac");
    }

    /** Le Java 11+ le plus récent trouvé sur la machine (exécutable javaw/java), ou null. */
    static File bestJava() {
        Set<File> homes = new LinkedHashSet<File>();
        String jh = System.getenv("JAVA_HOME");
        if (jh != null && !jh.isEmpty()) homes.add(new File(jh));
        if (windows()) {
            for (String base : new String[] { System.getenv("ProgramFiles"), System.getenv("ProgramW6432"), System.getenv("ProgramFiles(x86)"),
                    System.getenv("LOCALAPPDATA") == null ? null : System.getenv("LOCALAPPDATA") + "\\Programs" }) {
                if (base == null) continue;
                for (String vendor : new String[] { "Java", "Eclipse Adoptium", "Eclipse Foundation", "Microsoft", "Zulu", "Amazon Corretto", "BellSoft", "Semeru",
                        "OpenJDK", "AdoptOpenJDK", "ojdkbuild", "RedHat" }) {
                    addChildren(homes, new File(base, vendor));
                }
            }
            // Emplacements déclarés dans le registre (JDK installés ailleurs).
            for (String key : new String[] { "HKLM\\SOFTWARE\\JavaSoft\\JDK", "HKLM\\SOFTWARE\\JavaSoft\\JRE", "HKLM\\SOFTWARE\\Eclipse Adoptium",
                    "HKLM\\SOFTWARE\\Microsoft\\JDK", "HKLM\\SOFTWARE\\Azul Systems\\Zulu" }) {
                for (String line : run("reg", "query", key, "/s")) {
                    String t = line.trim();
                    int i = t.indexOf("REG_SZ");
                    if (i > 0 && (t.startsWith("JavaHome") || t.startsWith("Path"))) homes.add(new File(t.substring(i + 6).trim()));
                }
            }
        } else if (mac()) {
            for (String line : run("/usr/libexec/java_home", "-v", MIN + "+")) if (!line.trim().isEmpty()) homes.add(new File(line.trim()));
            for (String base : new String[] { "/Library/Java/JavaVirtualMachines", System.getProperty("user.home") + "/Library/Java/JavaVirtualMachines" }) {
                File[] kids = new File(base).listFiles();
                if (kids != null) for (File k : kids) homes.add(new File(k, "Contents/Home"));
            }
            homes.add(new File("/opt/homebrew/opt/openjdk/libexec/openjdk.jdk/Contents/Home"));
            homes.add(new File("/usr/local/opt/openjdk/libexec/openjdk.jdk/Contents/Home"));
        } else {
            addChildren(homes, new File("/usr/lib/jvm"));
            addChildren(homes, new File("/opt"));
            addChildren(homes, new File(System.getProperty("user.home"), ".jdks"));
            addChildren(homes, new File(System.getProperty("user.home"), ".sdkman/candidates/java"));
        }
        File best = null;
        int bestVer = 0;
        for (File h : homes) {
            File exe = executable(h);
            if (exe == null) continue;
            int v = version(h);
            if (v >= MIN && v > bestVer) {
                best = exe;
                bestVer = v;
            }
        }
        return best;
    }

    private static void addChildren(Set<File> homes, File dir) {
        File[] kids = dir.listFiles();
        if (kids == null) return;
        for (File k : kids) if (k.isDirectory()) homes.add(k);
    }

    private static File executable(File home) {
        String[] names = windows() ? new String[] { "javaw.exe", "java.exe" } : new String[] { "java" };
        for (String n : names) {
            File f = new File(new File(home, "bin"), n);
            if (f.isFile()) return f;
        }
        return null;
    }

    /** Version majeure d'un Java d'après son fichier « release » (sans l'exécuter). */
    private static int version(File home) {
        File rel = new File(home, "release");
        try {
            for (String line : Files.readAllLines(rel.toPath(), StandardCharsets.ISO_8859_1)) {
                if (line.startsWith("JAVA_VERSION=")) return major(line.substring("JAVA_VERSION=".length()));
            }
        } catch (Exception e) {
            // pas de fichier release
        }
        // Repli : le nom du dossier (jdk-21.0.2, jre1.8.0_513, temurin-17…).
        String n = home.getName().toLowerCase(Locale.ROOT).replaceAll("^[^0-9]*", "");
        return major(n);
    }

    private static List<String> run(String... cmd) {
        List<String> out = new ArrayList<String>();
        try {
            Process p = new ProcessBuilder(cmd).redirectErrorStream(true).start();
            p.getOutputStream().close();
            BufferedReader r = new BufferedReader(new InputStreamReader(p.getInputStream(), StandardCharsets.UTF_8));
            String l;
            while ((l = r.readLine()) != null) out.add(l);
            p.waitFor(10, TimeUnit.SECONDS);
        } catch (Exception e) {
            // commande absente
        }
        return out;
    }

    private static void tooOld() {
        try {
            UIManager.setLookAndFeel(UIManager.getSystemLookAndFeelClassName());
        } catch (Exception ignored) {
            // apparence par défaut
        }
        String url = "https://adoptium.net/fr/temurin/releases/?version=21";
        int r = JOptionPane.showConfirmDialog(null,
                "PrivaNAS a besoin de Java " + MIN + " ou plus récent.\n" + "Java installé : " + System.getProperty("java.version") + "\n\n"
                        + "Installe Java 21 (Temurin, gratuit) puis relance PrivaNAS.jar.\nOuvrir la page de téléchargement ?",
                "PrivaNAS — Java trop ancien", JOptionPane.YES_NO_OPTION, JOptionPane.WARNING_MESSAGE);
        if (r == JOptionPane.YES_OPTION) {
            try {
                Desktop.getDesktop().browse(new URI(url));
            } catch (Exception e) {
                JOptionPane.showMessageDialog(null, url);
            }
        }
        System.exit(1);
    }
}
