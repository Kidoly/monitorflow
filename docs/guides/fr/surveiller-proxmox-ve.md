---
title: "Comment surveiller Proxmox VE"
description: "Surveillez un nœud ou un cluster Proxmox VE via son API : quorum, nœuds en ligne, processeur et mémoire de chaque nœud, occupation de chaque stockage, erreurs de haute disponibilité et VM censées tourner, avec un jeton en lecture seule."
slug: surveiller-proxmox-ve
lang: fr
translation: monitor-proxmox-ve
---

# Comment surveiller Proxmox VE

Un nœud Proxmox VE héberge de nombreux conteneurs et machines virtuelles : quand le cluster perd le quorum, qu’un nœud décroche, qu’un stockage se remplit ou qu’une VM ne démarre pas, tous en pâtissent. MonitorFlow lit le cluster par l’API de Proxmox avec un jeton en lecture seule, et surveille le nœud lui-même comme tout serveur Linux.

## Pourquoi c’est important

Sur Proxmox, les problèmes partent de peu. Un stockage se remplit d’instantanés et de sauvegardes jusqu’à figer les VM en écriture. La mémoire d’un nœud est surallouée et le noyau tue une VM. Un lien corosync tombe, le cluster perd le quorum et sa configuration passe en lecture seule : impossible de démarrer, arrêter ou migrer une VM. Un nœud redémarre après une mise à jour et la VM marquée pour démarrer au boot reste éteinte. Une VM en haute disponibilité échoue deux fois à démarrer et Proxmox la laisse en `error`, en attendant quelqu’un.

## Ce que MonitorFlow vérifie

Le contrôle « Proxmox VE » lit l’API du cluster sur le port 8006, une fois par minute par défaut. Un seul contrôle couvre tout le cluster, nœuds et stockages compris : ajoutez-le sur **un** nœud, ou depuis un relais (plus bas), pas sur chaque nœud.

| Quoi | Instance | Métrique (`proxmox_...`) | Alerte par défaut |
| --- | --- | --- | --- |
| Quorum | | `quorate` : 1 tant que le cluster a le quorum. Un nœud seul n’en a pas à perdre, donc pas de `quorate` | Critique s’il est perdu, pendant 2 minutes |
| Nœuds en ligne | | `nodes`, `nodes_online` | |
| Chaque nœud | `pve-01` | `node_online` | Critique hors ligne, pendant 5 minutes |
| | | `node_cpu_usage_ratio`, `node_memory_used_bytes`, `node_memory_total_bytes`, `node_memory_usage_ratio` | Mémoire : avertissement au-delà de 90 %, critique au-delà de 95 %, pendant 10 minutes |
| Chaque stockage | `pve-01/local-zfs`, ou le seul nom du stockage s’il est partagé (NFS, Ceph) | `storage_active`, `storage_used_bytes`, `storage_total_bytes`, `storage_usage_ratio` | Avertissement plein à plus de 85 %, critique au-delà de 95 %, pendant 5 minutes |
| Haute disponibilité | | `ha_resources`, `ha_resources_error` : ressources dans l’état `error`, nommées dans l’étiquette `resources` | Critique aussitôt |
| VM et conteneurs | | `guests`, `guests_running` (modèles exclus), `guests_onboot_stopped` : ceux qui doivent démarrer au boot (`onboot`) et sont arrêtés, nommés dans l’étiquette `guests` | Avertissement, pendant 10 minutes |
| L’API | | `up` : 1 quand elle a répondu et accepté le jeton ; `response_seconds` | Critique si elle ne répond pas, pendant 2 minutes |

Un stockage partagé est une seule instance, puisque chaque nœud voit le même espace : un partage NFS plein donne une alerte, pas une par nœud. Quand un nœud ne l’atteint pas, `storage_active` vaut 0 et son étiquette `unreachable_from` nomme ce nœud. Les stockages et les VM d’un nœud hors ligne sont laissés à l’alerte de ce nœud.

L’agent du nœud donne aussi, sans rien à ajouter :

- **Espace disque** de chaque système de fichiers monté : avertissement quand il est plein à plus de 85 %, critique au-delà de 95 %, pendant 5 minutes. Voir [espace disque](surveiller-espace-disque.md).
- **Mémoire** et **CPU** du nœud lui-même, et une alerte **hors ligne** quand il ne s’est pas signalé depuis 5 minutes. Voir [CPU et mémoire](surveiller-cpu-memoire.md) et [serveur hors ligne](alerte-serveur-hors-ligne.md).

Le catalogue propose aussi « Interface web Proxmox active » (`pveproxy`), « L’interface web Proxmox répond » (port 8006) et « Service de cluster Proxmox actif » (`pve-cluster`), chacun critique en cas d’échec pendant 1 minute, pour les services dont dépend le contrôle de l’API.

## Donner à MonitorFlow un jeton en lecture seule

Le contrôle a besoin d’un jeton d’API avec le rôle intégré **PVEAuditor** : il lit la configuration et l’état des nœuds, des stockages et des VM, et ne peut rien démarrer, arrêter ni changer. En root sur n’importe quel nœud du cluster, créez un utilisateur pour MonitorFlow, sans mot de passe, pour que personne ne se connecte avec :

```sh
pveum user add monitorflow@pve --comment "MonitorFlow, read only"
pveum acl modify / --users monitorflow@pve --roles PVEAuditor
```

Puis son jeton, avec séparation des privilèges (le défaut), et le même rôle pour le jeton lui-même :

```sh
pveum user token add monitorflow@pve monitorflow --privsep 1 --comment "MonitorFlow check"
pveum acl modify / --tokens 'monitorflow@pve!monitorflow' --roles PVEAuditor
```

`pveum user token add` affiche `full-tokenid` (`monitorflow@pve!monitorflow`) et `value`, le secret. **Copiez `value` tout de suite** : Proxmox ne l’affiche qu’une fois. Avec la séparation des privilèges, le jeton ne peut jamais faire plus que ce que son utilisateur et ses propres droits permettent tous deux.

Réservez ce jeton au contrôle. Le jeton des [instantanés](#instantanés-avant-les-changements) peut revenir en arrière sur des VM ; il n’a pas sa place dans un contrôle de supervision.

## Reconnaître le certificat du nœud

L’API ne parle que HTTPS, et Proxmox signe le certificat de chaque nœud avec l’autorité propre au cluster, qu’aucune autre machine ne reconnaît. MonitorFlow vérifie le certificat avant d’envoyer le jeton : vous confirmez donc le certificat une fois, par son empreinte SHA-256. Lisez-la sur le nœud, au choix :

- Dans l’interface web de Proxmox, choisissez le nœud, puis « Système › Certificats » : l’« Empreinte » de `pveproxy-ssl.pem` s’il existe, sinon celle de `pve-ssl.pem`.
- Dans le shell du nœud : `openssl s_client -connect 127.0.0.1:8006 </dev/null 2>/dev/null | openssl x509 -noout -fingerprint -sha256`, et copiez ce qui suit `Fingerprint=`.

Si vous ajoutez le contrôle sans elle, sa première exécution échoue et son erreur affiche l’empreinte rencontrée : comparez-la avec celle du nœud avant de lui faire confiance.

Un nœud dont le certificat vient d’une autorité publique (ACME, réglé dans « Système › Certificats ») n’a pas besoin d’empreinte : contrôlez-le par le nom de son certificat plutôt que par `127.0.0.1`. Une empreinte épinglée échouerait à chaque renouvellement, tous les deux à trois mois. Le certificat propre à Proxmox dure deux ans.

## Mise en place

1. Installez l’agent sur le nœud : ouvrez « Paramètres › Ajouter des serveurs » et collez la commande dans le shell du nœud. Proxmox n’a pas `sudo` par défaut : en root, retirez le mot `sudo` de la commande.
2. Ouvrez « Parc », cliquez sur le nœud, ouvrez son onglet « Capteurs » et choisissez « Ajouter un contrôle ».
3. Dans « Trouver un contrôle », tapez `proxmox` et choisissez « Proxmox VE ».
4. Gardez « Adresse » à `127.0.0.1` et « ID du jeton » à `monitorflow@pve!monitorflow`, le jeton créé plus haut.
5. Collez le secret dans « Secret du jeton », et l’empreinte dans « Empreinte du certificat ».
6. « Vérifié depuis » : gardez « L’agent de ce serveur ». Si son administrateur a fixé des cibles de ports (`sensors.port_targets` dans `agent.toml`), `127.0.0.1:8006` doit en faire partie.
7. Sous « Ajouter à », gardez « Ce serveur seulement » : un nœud lit le cluster.
8. Laissez « Ajouter les alertes recommandées » activé, puis cliquez sur « Ajouter le contrôle ».

Une fois l’agent lancé, l’onglet « Capteurs » du nœud peut déjà indiquer « Proxmox VE is running » sous « Contrôles recommandés », avec la façon de créer le jeton. « Ajouter 3 contrôles… » ouvre les trois contrôles proposés, déjà remplis : le service `pveproxy`, le port 8006 et ce contrôle, chacun avec ses alertes. Sous « Proxmox VE », collez le secret et l’empreinte comme à l’étape 5, puis cliquez sur « Ajouter 3 contrôles ». Rien n’est ajouté tant que le secret manque.

Le secret est gardé scellé sur le serveur central, jamais réaffiché, jamais écrit dans le journal d’audit, et remis seulement à l’agent ou au relais qui fait le contrôle, par son lien chiffré.

**Depuis l’extérieur du cluster.** Quand le nœud qui fait le contrôle est arrêté, plus rien ne lit le cluster jusqu’à son retour (son alerte hors ligne se déclenche quand même). Pour continuer à surveiller, faites plutôt le contrôle depuis un relais du site : dans « Vérifié depuis », choisissez le relais, et dans « Adresse » l’adresse d’un nœud, ou son nom s’il a un certificat public. Un cluster sans agent peut aussi être un équipement (« Parc › Ajouter › Ajouter un équipement », avec l’adresse d’un nœud), dont le contrôle « Proxmox VE » se fait depuis le serveur central ou un relais.

### Par l’API

L’API publique ajoute le même contrôle : `POST /api/v1/servers/{id}/sensor_configs`, avec `default_alerts` pour ajouter les alertes recommandées, et `probe` à `central` ou à l’ID d’un relais pour le faire depuis l’extérieur. `GET /api/v1/check-templates` liste chaque métrique et chaque alerte.

```json
{
  "kind": "proxmox",
  "interval_ms": 60000,
  "params": {
    "host": "127.0.0.1",
    "token_id": "monitorflow@pve!monitorflow",
    "token": "3f2a7c1e-5b4d-4e8a-9c6f-0123456789ab",
    "fingerprint": "AB:CD:...:EF"
  },
  "default_alerts": true
}
```

La réponse indique `"secret_set": true` et ne renvoie jamais le jeton. Une mise à jour sans `token` le garde, tant que `host` et `port` ne changent pas : un jeton gardé ne suit jamais le contrôle vers une autre adresse. Une mise à jour avec une nouvelle `fingerprint` le garde aussi : c’est ainsi qu’on reconnaît un certificat renouvelé sans retaper le jeton.

Un contrôle sans `token` est refusé (400). Pour accepter plutôt la recommandation (`POST /api/v1/servers/{id}/recommendations/accept`), donnez au changement du contrôle Proxmox ses `params` avec `token`.

## Instantanés avant les changements

MonitorFlow peut aussi prendre un instantané Proxmox de la VM ou du conteneur d’un serveur avant qu’une commande de remédiation par l’IA ou une campagne de mises à jour ne le change, pour pouvoir revenir en arrière. Cela passe par l’API de Proxmox depuis le serveur central, et c’est désactivé par défaut : activez-le dans la section `[proxmox]` du `server.toml` du serveur central, avec une entrée `[[proxmox.clusters]]` par cluster (l’adresse de l’API de n’importe quel nœud et un jeton d’API). Donnez à ce jeton `VM.Snapshot`, `VM.Snapshot.Rollback` et `VM.Audit` sur les VM et les conteneurs, et `Datastore.Audit` ; son secret va dans un fichier que seul le serveur central lit. C’est un autre jeton que celui du contrôle : il peut changer les VM, et reste donc hors de la base de données. [`server.example.toml`](https://github.com/Kidoly/monitorflow/blob/main/deploy/config/server.example.toml) liste tous les réglages (en anglais). Chaque serveur est associé à sa VM ou à son conteneur tout seul ; la ligne « Retour arrière » des « Détails » du serveur montre l’association et permet de la corriger.

## Modifier l’alerte

Les alertes recommandées sont des alertes ordinaires. Dans l’onglet « Capteurs » du nœud, le contrôle Proxmox VE a sa propre ligne, avec le nombre de nœuds vus et le pire état parmi eux, puis une ligne par nœud, « en ligne » ou « hors ligne ». Pour changer une alerte, ouvrez le menu d’une ligne (**⋯**) et choisissez « Modifier ». « Avertissement à » et « Critique à » fixent les seuils en pourcentage, « Pendant au moins » combien de minutes le problème doit durer, et « Appliquer à » ce serveur seul ou tous ceux du site : un stockage fait pour être plein peut ainsi avoir ses propres seuils. Pour changer la fréquence de lecture du cluster, cliquez sur le contrôle. Pour un site, utilisez « Quand alerter » sur sa page « Alertes et contrôles ».

## Où part l’alerte

Chaque alerte s’affiche dans « Supervision › Incidents » et sur la page du nœud. Pour être prévenu, ajoutez un canal dans « Paramètres › Notifications » : e-mail, webhook, Slack, Teams ou Discord, pour tout, un client ou un site ; « Envoyer un test » le vérifie. Une alerte critique non acquittée en 15 minutes est aussi transmise aux administrateurs les plus proches qui ont indiqué comment les joindre sur la page « Astreinte ».

## Quand l’alerte se déclenche

```
Critical: proxmox_quorate is 0 on pve-01 (paris)
Critical: proxmox_node_online pve-03 is 0 on pve-01 (paris)
Warning: proxmox_storage_usage_ratio pve-01/local-zfs is 0.87 on pve-01 (paris)
Warning: proxmox_guests_onboot_stopped is 1 on pve-01 (paris)
```

Les ratios sont des fractions : `0.87` signifie 87 %. Par e-mail, l’objet reprend cette ligne après `[MonitorFlow]`, avec un lien vers l’alerte. Quand `proxmox_up` vaut 0, son étiquette `reason` dit pourquoi, et son étiquette `error` donne le détail :

| `reason` | Ce qu’il faut vérifier |
| --- | --- |
| `connect` | Rien ne répond à l’adresse et au port : `systemctl status pveproxy`, un pare-feu, ou les cibles de ports de l’agent |
| `tls` | Le certificat n’est pas reconnu, ou il a changé depuis que son empreinte a été confirmée : l’erreur donne l’empreinte rencontrée. Comparez-la avec celle du nœud, puis donnez la nouvelle au contrôle |
| `login` | Pas de jeton, ou Proxmox l’a refusé (401) : vérifiez l’ID et le secret du jeton, et qu’il n’a été ni supprimé ni expiré |
| `permission` | Le jeton n’a pas le droit de lire le cluster (403) : donnez à l’utilisateur et au jeton le rôle PVEAuditor sur `/`, comme plus haut |
| `timeout` | L’API n’a pas répondu à temps |
| `protocol` | L’API a répondu par une erreur |

Quand `up` vaut 1 mais porte une étiquette `unread`, le contrôle a lu le cluster sans l’état de haute disponibilité ou sans les réglages de certaines VM, et dit pourquoi : le plus souvent un jeton sans PVEAuditor sur `/`.

Cliquez sur « Prendre en charge », puis vérifiez :

1. **Quorum perdu :** `pvecm status` montre les votes ; `journalctl -u corosync -n 50` sur chaque nœud montre quel lien est tombé.
2. **Un nœud hors ligne :** s’il répond encore, puis `pvecm nodes` depuis un nœud qui a le quorum.
3. **Un stockage plein :** `pvesm status` donne l’occupation de chaque stockage ; les vieilles sauvegardes et les instantanés en sont la cause habituelle. Sur ZFS, `zfs list -o space` montre ce qui occupe la place.
4. **Une ressource de haute disponibilité en erreur :** `ha-manager status` la nomme. Réglez la cause d’après son journal de tâche, puis `ha-manager set vm:100 --state disabled` et `--state started` : Proxmox ne sort de `error` que par `disabled`.
5. **Une VM censée tourner :** l’étiquette `guests` de l’incident la nomme (`101 (db-01)`). `qm start 101`, ou `pct start 105` pour un conteneur, et le journal de tâche de son dernier démarrage disent ce qui l’a arrêtée.
6. **La mémoire d’un nœud :** `free -h` ; sur ZFS, l’ARC compte comme mémoire utilisée et la rend quand elle manque.

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Ouvrez ensuite « Paramètres › Ajouter des serveurs » dans l’interface web et collez la commande affichée sur chaque serveur. Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l’agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
