package fr.privahost.privanas;

/**
 * Point d'entrée du .jar, édition Java 8 (pour les Mac anciens qui n'ont que Java 8,
 * ex. Java d'Oracle / java.com). Toute l'appli est compilée pour Java 8 : on la lance directement.
 */
public final class Launcher {
    private Launcher() {
    }

    public static void main(String[] args) throws Exception {
        if (System.getProperty("os.name", "").toLowerCase().contains("mac")) {
            System.setProperty("apple.laf.useScreenMenuBar", "true");
            System.setProperty("apple.awt.application.name", "PrivaNAS");
        }
        PrivaNASApp.main(args);
    }
}
