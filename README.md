<div align="center">

# PrivaNAS

**Un système NAS complet, simple et français, à installer depuis une clé USB**

Disques de tailles différentes, parité, partages Windows/Mac/Linux, conteneurs, machines virtuelles,
sauvegardes Proxmox et terminal web, depuis une seule interface.

![Version](https://img.shields.io/badge/version-0.5.8-1f6feb)
![Debian](https://img.shields.io/badge/Debian-13%20trixie-A81D33)
![Rust](https://img.shields.io/badge/Rust-axum-000000)
![Licence](https://img.shields.io/badge/licence-MIT-green)

*Powered by [PrivaHost](https://privahost.fr)*

</div>

---

## Sommaire

- [En bref](#en-bref)
- [Fonctionnalités](#fonctionnalités)
- [Matériel conseillé](#matériel-conseillé)
- [Installation](#installation)
- [Premiers pas](#premiers-pas)
- [Utilisation](#utilisation)
  - [Stockage et parité](#stockage-et-parité)
  - [Partages et utilisateurs](#partages-et-utilisateurs)
  - [Conteneurs LXC](#conteneurs-lxc)
  - [Machines virtuelles](#machines-virtuelles)
  - [Sauvegardes Proxmox](#sauvegardes-proxmox)
  - [Réseau et pare-feu](#réseau-et-pare-feu)
  - [Mises à jour](#mises-à-jour)
  - [Application PC / Mac](#application-pc--mac)
- [Commandes utiles](#commandes-utiles)
- [Dépannage](#dépannage)
- [FAQ](#faq)
- [Pour les développeurs](#pour-les-développeurs)
  - [Architecture](#architecture)
  - [Mode simulation sous Windows](#mode-simulation-sous-windows)
  - [Construire l'ISO](#construire-liso)
  - [Publier une mise à jour signée](#publier-une-mise-à-jour-signée)
- [Sécurité](#sécurité)
- [Design et licences](#design-et-licences)
- [Feuille de route](#feuille-de-route)

---

## En bref

PrivaNAS est un OS pour NAS dans l'esprit d'OpenMediaVault ou d'Unraid :
une **Debian 13** minimale, livrée en **ISO installable**, pilotée par **privanasd**,
un démon Rust qui sert l'API et l'interface web.

1. Tu écris l'ISO sur une clé USB.
2. Tu installes PrivaNAS sur le PC qui servira de NAS (3 questions : nom, disque système, mot de passe root).
3. Tu ouvres `https://<ip-du-nas>` depuis ton navigateur et tu configures tout depuis l'interface.

---

## Fonctionnalités

| Domaine | Ce que fait PrivaNAS |
|---|---|
| **Stockage** | Disques de **tailles différentes** fusionnés en un seul volume (**mergerfs**), parité **SnapRAID** (1 à 6 disques), synchronisation et vérification planifiées, santé **SMART**, formatage ext4/XFS |
| **Partages** | **SMB** (Windows, macOS, Linux) et **NFS**, lecture seule, invité, droits par utilisateur, corbeille réseau, découverte automatique sur le réseau (Windows et macOS) |
| **Utilisateurs** | Comptes NAS avec **dossier personnel privé**, mot de passe Samba |
| **Fichiers** | Gestionnaire de fichiers web : envoi, téléchargement, renommage, suppression, création de dossiers |
| **Conteneurs LXC** | Images officielles ou modèles Proxmox `.tar.zst`, NAT ou IP du réseau local, IP fixe, DNS, VPN (TUN), redirections de ports, partages montés, console |
| **Machines virtuelles** | QEMU/KVM + libvirt, ISO envoyée ou téléchargée, UEFI, mode Windows, **écran dans le navigateur** (noVNC), console série |
| **Proxmox** | Sauvegardes de **plusieurs serveurs** Proxmox VE sur le NAS (NFS), choix des VM/CT, planification, rétention, sauvegarde immédiate |
| **Réseau** | IP fixes multiples, DNS, **pare-feu** nftables, **retour arrière automatique en 90 s** si tu perds l'accès |
| **Terminal web** | Shell root dans le navigateur, console des conteneurs et des VM |
| **Tableau de bord** | CPU par cœur, températures, mémoire, pool, trafic réseau en direct |
| **Mises à jour** | Automatiques, binaires **signés ed25519**, mises à jour Debian depuis l'interface |
| **Application PC/Mac** | Parcours et transfert de fichiers, **partages montés automatiquement comme disques** (`PrivaNAS.jar` pour Windows, macOS et Linux ; Windows `.exe`, macOS `.dmg`) |

---

## Matériel conseillé

| Élément | Minimum | Conseillé |
|---|---|---|
| Processeur | 64 bits (amd64), 2 cœurs | Virtualisation (VT-x / AMD-V) activée dans le BIOS pour les VM |
| Mémoire | 2 Go | 4 Go et plus (conteneurs, VM) |
| Disque système | 16 Go | SSD de 64 Go et plus |
| Disques de données | 1 | 2 de données + 1 de parité (la parité doit être au moins aussi grande que le plus gros disque de données) |
| Réseau | Ethernet | Ethernet Gigabit, réservation DHCP sur ta box |

Pour tester dans Proxmox : une VM de 2 Go de RAM, un disque système de 16 Go et 3 ou 4 disques supplémentaires (ex. 2 × 20 Go de données et 1 × 32 Go de parité).

---

## Installation

### 1. Récupérer l'ISO

Télécharge **`privanas-0.5.8-amd64.iso`** dans les [Releases](https://github.com/elronnegame-sketch/privanas/releases) et vérifie son empreinte avec le fichier `SHA256SUMS` :

```bash
sha256sum -c SHA256SUMS            # Linux / macOS
```
```powershell
Get-FileHash privanas-0.5.8-amd64.iso -Algorithm SHA256   # Windows
```

Tu peux aussi [construire l'ISO](#construire-liso) toi-même depuis ce dépôt.

### 2. Écrire l'ISO sur une clé USB

- **Windows** : [Rufus](https://rufus.ie), [balenaEtcher](https://etcher.balena.io), ou le script fourni (PowerShell en administrateur, il refuse tout disque qui n'est pas une clé USB) :

  ```powershell
  powershell -ExecutionPolicy Bypass -File tools\ecrire-cle-usb.ps1 -Disk 1 -Iso C:\chemin\privanas-amd64.hybrid.iso
  ```

- **Linux / macOS** :

  ```bash
  sudo dd if=privanas-amd64.hybrid.iso of=/dev/sdX bs=4M status=progress conv=fsync
  ```

### 3. Installer

1. Démarre le PC sur la clé USB et choisis **Installer PrivaNAS (graphique)**. Le mode texte, le mode expert, le mode secours et le système live sont dans les menus.
2. L'installateur est préréglé en français. Il ne demande que :
   - le **nom du serveur** ;
   - le **disque système** (jamais choisi automatiquement : on ne devine pas quel disque effacer) ;
   - le **mot de passe root**.
3. Après le redémarrage, l'écran du NAS affiche l'adresse de l'interface.

---

## Premiers pas

Ouvre **`https://<ip-du-nas>`**. Le certificat est auto-signé : accepte l'avertissement la première fois. L'interface répond aussi en `http://<ip-du-nas>` sur le réseau local.

1. **Crée le compte administrateur** (8 caractères minimum).
2. **Disques** : formate les disques vides.
3. **Stockage** : attribue les rôles **Données** et **Parité**, puis applique.
4. **Utilisateurs** : crée un compte. Son dossier personnel est créé dans le pool.
5. **Partages** : crée un partage, puis ouvre-le :
   - Windows : `\\<ip-du-nas>\<partage>`
   - macOS : `smb://<ip-du-nas>/<partage>`
   - Linux : `smb://<ip-du-nas>/<partage>` ou montage NFS
6. **Stockage** : lance une première synchronisation SnapRAID et active la planification.

---

## Utilisation

### Stockage et parité

- Les disques de données sont montés par UUID dans `/srv/disks/dataN` et fusionnés par **mergerfs** dans `/srv/pool`. Tu peux mélanger des tailles différentes et en ajouter plus tard.
- La parité **SnapRAID** (`/srv/disks/parityN`) permet de reconstruire un ou plusieurs disques morts, selon le nombre de disques de parité.
- Planification par défaut : **synchronisation quotidienne à 3 h**, **scrub hebdomadaire le dimanche à 5 h**. Les deux s'activent dans l'interface.
- **Disques** : inventaire, santé SMART, formatage. Le formatage refuse le disque système, les disques du pool et les partitions montées, et demande de retaper le nom du disque.

### Partages et utilisateurs

- Par partage : SMB et/ou NFS, commentaire, lecture seule, accès invité, utilisateurs autorisés (vide = tous), corbeille `.recycle/<utilisateur>`.
- NFS : clients autorisés (ex. `192.168.1.0/24`), `fsid` stable, option sans *root squash* (utilisée pour Proxmox).
- Les utilisateurs NAS n'ont pas de shell, seulement l'accès aux partages, à leur dossier personnel (`/srv/pool/homes/<utilisateur>`, privé) et à l'application PC/Mac.
- Découverte réseau : le NAS apparaît dans l'explorateur Windows (wsdd2) et dans le Finder macOS (Avahi/mDNS).

### Conteneurs LXC

- **Image** : catalogue officiel images.linuxcontainers.org, ou **modèle local** (`.tar.zst`, `.tar.xz`, `.tar.gz`, par exemple les modèles CT Proxmox) envoyé depuis le navigateur ou téléchargé depuis une URL.
- **Réseau** :
  - `nat` : réseau interne `lxcbr0` (10.0.3.0/24), sortie Internet par le NAS ;
  - `lan` : le conteneur a **sa propre IP sur ton réseau local** (le NAS lui-même ne peut pas le joindre, limite du macvlan) ;
  - DHCP ou **IP fixe**, DNS au choix, option **TUN** pour un VPN (WireGuard, OpenVPN, Tailscale) ;
  - **redirections de ports** du NAS vers le conteneur (mode NAT avec IP fixe). Les ports du NAS (22, 53, 80, 443, 445, 2049…) sont protégés.
- Démarrage automatique, limite mémoire, partages montés dans `/mnt/<partage>`, console dans le terminal web.

### Machines virtuelles

- QEMU/KVM avec **libvirt** : disques qcow2 dans `/srv/pool/vms`, ISO dans `/srv/pool/isos`.
- vCPU, mémoire, disque, **UEFI**, démarrage automatique, **mode Windows** (SATA, e1000e, VGA).
- Réseau NAT ou réseau local (macvtap).
- **Écran** dans le navigateur (VNC local relayé vers noVNC, jamais exposé au réseau) et **console série** (`Ctrl+]` pour quitter).
- Sans virtualisation activée dans le BIOS, les VM tournent en émulation, très lentement.

### Sauvegardes Proxmox

Sur chaque nœud Proxmox, crée un jeton API :

```bash
pveum user token add root@pam privanas --privsep 0
```

Dans PrivaNAS, page **Proxmox** :
1. ajoute le serveur : `https://<ip-proxmox>:8006`, `root@pam!privanas` et le secret affiché ;
2. choisis les VM/CT à sauvegarder (vide = toutes), la planification (ex. `02:00`, `sun 03:00`) et le nombre de sauvegardes à garder ;
3. clique sur **Configurer la sauvegarde**.

PrivaNAS ouvre le partage NFS `proxmox-backup` aux nœuds, ajoute le stockage `privanas` dans le datacenter (un **sous-dossier par serveur**, pour que deux serveurs aient chacun leur VM 100 sans mélange) et crée le job de sauvegarde. Recommence pour chaque serveur.

### Réseau et pare-feu

- Par interface : DHCP ou jusqu'à 16 IP fixes, passerelle, DNS.
- **Pare-feu** : tout est refusé sauf les réseaux de confiance (par défaut 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16), le pont des conteneurs, ICMP, DHCP et les ports publics que tu choisis (ex. `443/tcp`, `51820/udp`).
- **Retour arrière en 90 s** : après chaque changement, tu dois confirmer depuis l'interface, éventuellement depuis la nouvelle adresse. Sinon, l'ancienne configuration revient toute seule.

### Mises à jour

- **PrivaNAS** : vérification 10 min après le démarrage puis toutes les 6 h si l'option est active. Le binaire est téléchargé, son **SHA-256 et sa signature ed25519** sont vérifiés, puis le service redémarre. Les conteneurs, VM et montages continuent de tourner.
- **Debian** : bouton de mise à jour `apt` dans l'interface.
- Envoi manuel d'un binaire possible depuis l'interface (administrateur uniquement).

### Application PC / Mac

#### PrivaNAS.jar : un seul fichier pour Windows, macOS et Linux

![Application PrivaNAS](client-java/docs/capture.png)

![Connexion à PrivaNAS](client-java/docs/connexion.png)

Télécharge **`PrivaNAS.jar`** dans les [Releases](https://github.com/elronnegame-sketch/privanas/releases) et double-clique dessus. C'est le même fichier sur tous les systèmes. Il faut **Java 11 ou plus récent** ([Adoptium Temurin](https://adoptium.net), gratuit). Si le double-clic ouvre un vieux Java 8 (fréquent sous Windows), l'appli trouve toute seule le Java récent installé et se relance avec.

Version actuelle : **1.1.1** (voir le [journal des modifications](client-java/CHANGELOG.md)).

**Mac sans Java 11 ?** Télécharge plutôt **`PrivaNAS-Java8.jar`** : la même application, compatible avec le Java 8 de java.com (macOS 10.8 et plus récent). Voir [client-java8](client-java8/README.md).

```bash
java -jar PrivaNAS.jar     # si le double-clic n'ouvre rien
```

- **Thème sombre** de PrivaNAS, mêmes couleurs que l'interface web (fond `#070A11`, accent `#4C86FF`) : barre latérale des partages, fil d'Ariane, boutons modernes.
- Trouve tout seul les NAS du réseau local, ou se connecte à une adresse saisie.
- Jumelage avec un compte NAS ou administrateur : l'appareil reçoit un **jeton**, le mot de passe n'est pas gardé.
- Parcours des partages et du dossier personnel, **envoi** (bouton ou **glisser-déposer**, dossiers compris), **téléchargement** dans Téléchargements, ouverture avec l'application par défaut, renommage, suppression, nouveau dossier.
- Fichiers déjà présents : proposition de les remplacer. Programmes et scripts (`.exe`, `.bat`, `.sh`…) jamais ouverts directement.
- **Disques sur le PC** : à la connexion avec un compte utilisateur NAS, chaque partage accessible est monté automatiquement comme disque (voir ci-dessous).
- **Déconnecter cet ordinateur** révoque son jeton sur le NAS, démonte les disques et oublie les identifiants.
- Jeton enregistré dans le profil utilisateur, lisible par ce seul compte (`%APPDATA%\PrivaNAS` sous Windows, `~/Library/Application Support/PrivaNAS` sous macOS, `~/.config/privanas` sous Linux).

Raccourcis : `Entrée` ouvrir, `Retour arrière` dossier précédent, `F2` renommer, `Suppr` supprimer, `F5` actualiser.

##### Disques sur le PC

| Système | Montage |
|---|---|
| **Windows** | Lecteur réseau, lettres libres à partir de `Z:`, nommé « `<partage>` (PrivaNAS) » dans l'Explorateur. Reconnexion automatique à l'ouverture de session grâce au **Gestionnaire d'identifiants Windows** |
| **macOS** | Dans `/Volumes`, visible dans le Finder |
| **Linux** | Via `gio` / GVfs |

- Le mot de passe n'est **jamais enregistré par l'appli** ni passé en ligne de commande.
- Le compte administrateur de l'interface web n'est **pas un compte Samba** : pour avoir les disques, connecte-toi avec un **compte utilisateur NAS** (sinon l'appli le demande).

##### Dépannage des disques

**Windows 11 24H2 : accès refusé au partage**
La signature SMB est exigée et l'accès invité est refusé. Utilise un compte utilisateur NAS, pas l'accès invité.

**Aucun disque ne se monte**
Vérifie que le port **445** (SMB) du NAS est joignable depuis le PC (pare-feu, VPN, réseau invité).

**Erreur 1219 : « plusieurs connexions au même serveur avec des identifiants différents »**
Windows garde déjà une connexion au NAS avec un autre compte. Supprime-la, puis reconnecte-toi dans l'appli :

```powershell
net use \\<ip-du-nas> /delete
```

**macOS : demande d'autorisation**
Autorise l'appli dans **Réglages Système** si macOS le demande, puis reconnecte-toi.

Compiler soi-même (JDK 11+, aucune dépendance) :

```bash
cd client-java
javac --release 11 -encoding UTF-8 -d build $(find src -name '*.java')
jar --create --file PrivaNAS.jar --main-class fr.privahost.privanas.PrivaNASApp -C build .
```

#### Application native (Tauri)

Application **Tauri 2** dans `client/` :
- trouve le NAS sur le réseau local, se jumelle avec un compte administrateur ou utilisateur ;
- parcourt, envoie, télécharge, ouvre, renomme, supprime des fichiers ;
- **monte le partage** en un clic (`net use` sous Windows, `smb://` dans le Finder sous macOS).

Le NAS ne garde que l'empreinte SHA-256 du jeton de l'appareil. Les appareils sont listés et révocables dans l'interface.

Les installateurs Windows (`.exe`) et macOS (`.dmg`, Apple Silicon et Intel) sont construits par GitHub Actions à chaque tag `client-v*`. Sur macOS, au premier lancement : clic droit → **Ouvrir**.

---

## Commandes utiles

Sur le NAS, en root (SSH ou terminal web) :

```bash
systemctl status privanasd          # état du démon
journalctl -u privanasd -f          # journal en direct
findmnt /srv/pool                   # le pool est-il monté ?
systemctl start srv-pool.mount      # remonter le pool
snapraid status                     # état de la parité
snapraid sync                       # synchronisation manuelle
smartctl -a /dev/sda                # santé d'un disque
lxc-ls -f                           # conteneurs
virsh list --all                    # machines virtuelles
```

Autoriser un nom d'hôte supplémentaire (accès par un nom de domaine ou un proxy) :

```bash
systemctl edit privanasd
# ajouter :
# [Service]
# Environment=PRIVANAS_ALLOWED_HOSTS=nas.mondomaine.fr
systemctl restart privanasd
```

---

## Dépannage

**L'interface affiche « 421 »**
Tu l'ouvres avec un nom d'hôte non autorisé (protection anti DNS rebinding). Utilise l'IP du NAS, `<nom>.local`, ou ajoute le nom dans `PRIVANAS_ALLOWED_HOSTS` (voir ci-dessus).

**Le pool n'est plus monté après une mise à jour**

```bash
findmnt /srv/pool || systemctl start srv-pool.mount
systemctl restart nfs-server
```

**Proxmox : « mount system call failed » ou « Stale file handle »**
Relance `systemctl restart nfs-server` sur le NAS. Sur le nœud Proxmox : `umount -f -l /mnt/pve/privanas`, puis `pvesm status`.

**J'ai perdu l'accès après un changement réseau**
Attends 90 secondes : l'ancienne configuration revient toute seule.

**Les VM sont très lentes**
Active la virtualisation (Intel VT-x / AMD SVM) dans le BIOS.

**Un conteneur en mode `lan` est injoignable depuis le NAS**
C'est normal (macvlan). Il est joignable depuis les autres machines du réseau.

**Le NAS reçoit deux adresses IP**
Une ancienne configuration ifupdown double celle de PrivaNAS. Les blocs ifupdown des interfaces gérées sont neutralisés automatiquement. Vérifie `/etc/network/interfaces`.

---

## FAQ

**Quelle différence avec un RAID classique ?**
Avec mergerfs + SnapRAID, chaque disque garde ses fichiers lisibles seul, tu peux mélanger des tailles différentes et ajouter un disque à tout moment. La parité est calculée à la synchronisation, pas en temps réel : c'est idéal pour des fichiers qui changent peu (films, photos, sauvegardes).

**Puis-je l'installer sur une Debian existante ?**
Le chemin prévu est l'ISO. Le démon peut être compilé et lancé sur une Debian 13 (voir [Pour les développeurs](#pour-les-développeurs)), mais les paquets et réglages de l'ISO sont alors à reproduire.

**L'interface est-elle accessible depuis Internet ?**
Pas par défaut : le pare-feu n'autorise que les réseaux privés. Pour un accès distant, préfère un VPN (WireGuard, Tailscale) ou un tunnel Cloudflare.

**Mes données sont-elles perdues si le disque système meurt ?**
Non. Les données sont sur les disques du pool. Réinstalle PrivaNAS, puis réattribue les disques dans **Stockage**.

---

## Pour les développeurs

### Architecture

```
privanas/
├── src/            démon privanasd (Rust / axum)
├── web/            interface web (index.html, app.js, style.css) + vendor/ (xterm.js, noVNC, polices)
├── client/         application PC/Mac native (Tauri 2 : src-tauri/ + ui/)
├── client-java/    application PrivaNAS.jar (Java Swing, un seul fichier, sans dépendance)
├── client-java8/   édition Java 8 de PrivaNAS.jar pour les vieux Mac (PrivaNAS-Java8.jar)
├── iso/            construction de l'ISO (build.sh, publish.sh, config/ live-build, branding/)
├── tools/          ecrire-cle-usb.ps1, smoke-test.ps1
├── .github/workflows/client.yml        build de l'application Mac/Windows
└── .github/workflows/client-java8.yml  build de PrivaNAS-Java8.jar (tag java8-v*)
```

| Module | Rôle |
|---|---|
| `main.rs` | Point d'entrée, sous-commandes (`net-rollback`), routeur et état partagé |
| `auth.rs` | Compte administrateur (Argon2), sessions, accès par session ou jeton d'appareil, contrôle `Host` et `Origin` |
| `tls.rs` | HTTPS sur le port 443, certificat auto-signé généré au premier démarrage |
| `safefs.rs` | Accès disque sans jamais suivre de lien symbolique |
| `devices.rs` | Jumelage et révocation des appareils (jetons stockés en SHA-256) |
| `files.rs` | Fichiers confinés à `/srv/pool` |
| `disks.rs` | Inventaire, SMART, formatage |
| `storage.rs` | mergerfs, `fstab`, `snapraid.conf`, timers |
| `shares.rs` | Samba et exports NFS |
| `users.rs` | Utilisateurs NAS et dossiers personnels |
| `services.rs` | `systemctl` sur une liste blanche de services |
| `containers.rs` · `ctnet.rs` · `images.rs` | Conteneurs LXC, réseau, modèles |
| `vms.rs` | Machines virtuelles libvirt, relais VNC pour noVNC |
| `shell.rs` | Terminal web (PTY ↔ xterm.js) |
| `netcfg.rs` | Réseau du NAS, pare-feu, retour arrière |
| `updates.rs` | Canal de mise à jour signé, clés SSH root |
| `proxmox.rs` | Client API Proxmox VE multi-serveurs |
| `metrics.rs` · `jobs.rs` · `system.rs` | Métriques, tâches longues, système |
| `exec.rs` · `error.rs` · `web.rs` | Exécution sans shell, erreurs, interface embarquée et CSP |

Fichiers système gérés par `privanasd` (il ne touche qu'à ce qu'il possède) :

| Fichier | Contenu |
|---|---|
| `/etc/fstab` | bloc `# BEGIN privanas … # END privanas` |
| `/etc/snapraid.conf` | entièrement généré |
| `/etc/samba/privanas-shares.conf` | partages SMB |
| `/etc/exports.d/privanas.exports` | partages NFS |
| `/etc/systemd/network/10-privanas-<interface>.network` | réseau |
| `/etc/privanas/firewall.nft`, `forwards.nft` | pare-feu, redirections |
| `/var/lib/lxc/<nom>/config` | bloc `# BEGIN privanas … # END privanas` |
| `/etc/privanas/*.json` | état (0700, fichiers sensibles en 0600) |
| `/etc/privanas/tls/` | certificat HTTPS |

### Mode simulation sous Windows

Hors Linux, le démon passe tout seul en **mode simulation** : faux disques, conteneurs et VM, aucune commande système, fichiers écrits sous `./dev-root`.

```bash
cargo run          # puis http://localhost:8080
cargo test
```

| Variable | Rôle |
|---|---|
| `PRIVANAS_DRY_RUN=1` | Force la simulation sous Linux |
| `PRIVANAS_LISTEN` | Adresse HTTP (défaut `0.0.0.0:8080`, `0.0.0.0:80` dans l'ISO) |
| `PRIVANAS_TLS_LISTEN` | Adresse HTTPS (défaut `0.0.0.0:443` sous Linux) |
| `PRIVANAS_ALLOWED_HOSTS` | Noms d'hôte supplémentaires acceptés |

Application PC/Mac en local (nécessite `tauri-cli` 2) :

```bash
cd client
cargo tauri build
```

Tests d'API contre l'aperçu local : `tools\smoke-test.ps1`.

### Construire l'ISO

Sur une **Debian 13** (VM ou CT LXC **privilégiée** : live-build doit monter des systèmes de fichiers) :

```bash
sudo ./iso/build.sh
```

Le script installe live-build et Rust, compile `privanasd`, génère la configuration live-build (installateur graphique, firmware non libres), applique `iso/config/` (paquets, hook, unités systemd, Samba, preseed) et le branding, puis produit `iso/build/privanas-amd64.hybrid.iso` (15 à 40 minutes).

Pour prérégler un canal de mise à jour automatique dans l'ISO :

```bash
sudo PRIVANAS_UPDATE_URL=https://<serveur>/privanas ./iso/build.sh
```

### Publier une mise à jour signée

Dans la machine de construction, après avoir augmenté `version` dans `Cargo.toml` :

```bash
./iso/publish.sh "notes de version"
```

Le script compile, **signe le binaire** avec la clé privée ed25519 `/root/privanas-signing/ed25519.pem` et dépose dans `/root/dist` : `privanasd`, `latest.json` (`version`, `file`, `sha256`, `sig`, `notes`) et `maj.sh` (installation manuelle). Sans la clé privée, rien n'est publié.

Créer une nouvelle clé de signature :

```bash
install -d -m 700 /root/privanas-signing
openssl genpkey -algorithm ed25519 -out /root/privanas-signing/ed25519.pem
chmod 600 /root/privanas-signing/ed25519.pem
# clé publique à copier dans UPDATE_PUBKEY (src/updates.rs) :
openssl pkey -in /root/privanas-signing/ed25519.pem -pubout -outform DER | tail -c 32 | base64
```

Changer de clé impose de publier une version contenant la nouvelle clé publique, signée avec l'**ancienne**.

---

## Sécurité

- **Compte administrateur** : hash Argon2, cookie `HttpOnly` + `SameSite=Strict`, session de 12 h ; changer le mot de passe déconnecte les autres sessions. Chaque connexion ratée coûte 1 seconde.
- **HTTPS** sur le port 443 avec certificat auto-signé. HTTP reste disponible sur le réseau local.
- **Utilisateurs NAS** (application) : accès à `/api/files` uniquement, jamais à l'administration.
- **Anti DNS rebinding** : en-tête `Host` limité aux IP, `localhost`, au nom du NAS et à `<nom>.local` / `<nom>.lan` (sinon `421`).
- **Anti-CSRF** : `Origin` vérifié sur toute requête qui modifie quelque chose.
- **Liens symboliques** : le module `safefs` ouvre chaque composant avec `openat(O_NOFOLLOW)`. Un lien déposé dans un partage ou un conteneur ne permet jamais de sortir de sa zone.
- **Mises à jour signées** ed25519 : clé publique intégrée au binaire, vérification SHA-256 + signature + version + format avant installation. La clé privée n'est jamais dans le dépôt.
- **Export NFS root pour Proxmox** : ouvert uniquement à des adresses IP uniques validées, jamais à `*` ou à une plage.
- Commandes lancées **sans shell**, arguments validés. CSP stricte, `X-Frame-Options: DENY`.
- VNC des VM uniquement sur `127.0.0.1`. Clés d'hôte SSH régénérées au premier démarrage de chaque installation.

---

## Design et licences

L'interface reprend la charte graphique de **[privahost.fr](https://privahost.fr)**. Les polices sont embarquées et fonctionnent hors ligne.

| Composant | Licence |
|---|---|
| PrivaNAS (`privanasd`, interface, application) | **MIT** |
| [xterm.js](https://github.com/xtermjs/xterm.js) + addon fit | MIT |
| [noVNC](https://github.com/novnc/noVNC) 1.5.0 | MPL 2.0 (`web/vendor/novnc-LICENSE.txt`) |
| Bricolage Grotesque, Hanken Grotesk, JetBrains Mono | SIL OFL 1.1 (`web/vendor/fonts/OFL-*.txt`) |

---

## Feuille de route

- [x] ISO prête à télécharger dans les Releases
- [x] Application Java en un seul fichier pour Windows, macOS et Linux
- [x] Partages montés comme disques sur le PC (application Java 1.1.0)
- [x] Édition Java 8 pour les Mac sans Java 11 (PrivaNAS-Java8.jar)
- [ ] Certificat HTTPS Let's Encrypt
- [ ] Application macOS signée et notarisée (secrets `APPLE_*` prêts dans le workflow)
- [ ] Rôles et droits par utilisateur dans l'administration

---

<div align="center">

**PrivaNAS** · Powered by [PrivaHost](https://privahost.fr)

</div>
