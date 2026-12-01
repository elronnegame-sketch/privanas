# PrivaNAS — édition Java 8 (Mac)

Même application que `client-java/` (PrivaNAS.jar, Java 11+), mais **compatible Java 8** pour les Mac
qui n'ont que le Java d'Oracle / java.com (ou qui ne peuvent pas installer Java 11+).

## Différences avec la version Java 11

- Réseau via `HttpURLConnection` au lieu de `java.net.http.HttpClient`.
- Pas de relance vers un Java plus récent : le lanceur démarre l'appli directement.
- À l'expiration d'une commande de montage, seul le processus principal est tué (pas ses sous-processus,
  `ProcessHandle` n'existe pas en Java 8).

Java 7 n'est pas visé : le code utilise des lambdas (Java 8 minimum). Java 8 est disponible sur
tous les macOS depuis 10.8.

## Ouvrir PrivaNAS sur Mac (première fois)

L'application n'est pas signée par Apple : au premier lancement, macOS affiche « développeur non identifié »
ou « Apple n'a pas pu vérifier… ». C'est normal, et ça ne se fait **qu'une seule fois** :

- **macOS 14 Sonoma et plus ancien** : clic droit (ou Ctrl+clic) sur `PrivaNAS-Java8.jar` → **Ouvrir** → **Ouvrir**.
- **macOS 15 Sequoia et plus récent** : double-clique une fois (macOS refuse), puis va dans
  **Réglages Système → Confidentialité et sécurité**, descends et clique sur **Ouvrir quand même**.
- **Ou dans le Terminal** (toutes versions) :

  ```bash
  xattr -d com.apple.quarantine ~/Downloads/PrivaNAS-Java8.jar
  java -jar ~/Downloads/PrivaNAS-Java8.jar
  ```

Pour supprimer complètement cet avertissement, l'application devrait être signée et notarisée avec un compte
Apple Developer (payant).

## Compilation

Automatique sur GitHub (workflow `PrivaNAS Java 8 (Mac)`), ou en local avec un JDK 8+ :

```bash
javac -encoding UTF-8 --release 8 -d out $(find src -name '*.java')
printf 'Main-Class: fr.privahost.privanas.Launcher\n' > manifest.txt
jar cfm PrivaNAS-Java8.jar manifest.txt -C out .
```
