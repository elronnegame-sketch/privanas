# Journal des modifications : PrivaNAS.jar

## 1.1.1

### Corrigé

- **« A Java Exception has occurred » au double-clic** : sous Windows, le double-clic sur un `.jar` lance souvent le vieux Java 8 de java.com même quand un Java récent est installé. Le `.jar` démarre maintenant par un petit lanceur compatible Java 8 qui cherche le Java 11+ le plus récent de l'ordinateur (Program Files, registre, `JAVA_HOME`, `/usr/libexec/java_home`, `/usr/lib/jvm`…) et relance l'appli avec lui. S'il n'y en a aucun, une fenêtre explique quoi installer (Java 21 Temurin).

## 1.1.0

### Nouveautés

- **Thème sombre** de PrivaNAS, mêmes couleurs que l'interface web (fond `#070A11`, accent `#4C86FF`).
- Nouvelle mise en page : **barre latérale des partages**, **fil d'Ariane**, boutons modernes.
- **Disques sur le PC** : à la connexion avec un compte utilisateur NAS, chaque partage accessible est monté automatiquement comme disque :
  - **Windows** : lecteur réseau, lettres libres à partir de `Z:`, nommé « `<partage>` (PrivaNAS) » dans l'Explorateur, reconnexion automatique à l'ouverture de session grâce au Gestionnaire d'identifiants Windows ;
  - **macOS** : dans `/Volumes`, visible dans le Finder ;
  - **Linux** : via `gio` / GVfs.
- Le mot de passe n'est jamais enregistré par l'appli ni passé en ligne de commande.
- **Déconnecter cet ordinateur** démonte aussi les disques et oublie les identifiants.
- Le compte administrateur de l'interface web n'étant pas un compte Samba, l'appli demande un compte utilisateur NAS pour monter les disques.

### Remplacé

- Le bouton **Monter le partage** (ouverture de `\\nas\partage` ou `smb://`) laisse place au montage automatique des disques et au bouton **Disques sur ce PC** (monter ou remonter les disques à la demande).

## 1.0.0

Première version.

- **Découverte du NAS** sur le réseau local, ou connexion à une adresse saisie.
- **Jumelage par jeton** avec un compte NAS ou administrateur : le mot de passe n'est pas gardé.
- Parcours des partages et du dossier personnel, **envoi** (bouton ou **glisser-déposer**, dossiers compris), **téléchargement**, ouverture avec l'application par défaut, renommage, suppression, nouveau dossier.
- **Déconnecter cet ordinateur** : révocation du jeton sur le NAS.
- Un seul fichier pour Windows, macOS et Linux, **Java 11 ou plus récent**, sans dépendance.
