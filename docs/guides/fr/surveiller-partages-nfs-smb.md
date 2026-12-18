---
title: "Comment surveiller les partages de fichiers NFS et SMB"
description: "Soyez alerté quand un serveur de fichiers ne répond plus en NFS ou SMB, que son service s'arrête, ou qu'un partage monté sur un client Linux se remplit."
slug: surveiller-partages-nfs-smb
lang: fr
translation: monitor-nfs-smb-shares
---

# Comment surveiller les partages de fichiers NFS et SMB

Quand un serveur de fichiers ne répond plus, toutes les machines qui en dépendent le ressentent en même temps. MonitorFlow surveille le serveur, les partages côté clients et leur espace libre.

## Pourquoi c'est important

Un serveur de fichiers s'arrête après une mise à jour, un changement réseau ou un service planté. Les clients ne plantent pas : leurs processus attendent le montage, une sauvegarde ne finit jamais, une application web ne répond plus. Le premier signalement est « le serveur est lent », pas « le partage est tombé ».

## Ce que MonitorFlow vérifie

| Entrée du catalogue | Où | Ce qu'elle fait | Alerte à l'ajout |
| --- | --- | --- | --- |
| « NFS répond » | Linux | Le port 2049 accepte les connexions TCP. Métrique `port_2049_up` | Critique quand il échoue, pendant 1 minute |
| « Le partage de fichiers répond (SMB) » | Linux, Windows | Le port 445 accepte les connexions TCP. Métrique `port_445_up` | Critique quand il échoue, pendant 1 minute |
| « Un service tourne » | Linux | L'unité du serveur de fichiers : `nfs-server` pour NFS, `smbd` pour Samba sous Debian et Ubuntu, `smb` sous RHEL et Rocky | Critique quand elle s'arrête, pendant 1 minute |
| « Un service Windows tourne » | Windows | `LanmanServer`, le service de partage de fichiers de Windows | Critique quand il s'arrête, pendant 1 minute |
| « Espace disque » | Linux | Intégré : espace utilisé sur chaque point de montage, partages NFS et SMB compris. Métrique `disk_used_ratio` | Avertissement au-delà de 85 % d'occupation, critique au-delà de 95 %, pendant 5 minutes |

Un contrôle de port se connecte depuis l'agent, à `127.0.0.1` par défaut : sur le serveur de fichiers, il vérifie que celui-ci répond. Sur un client, saisissez plutôt le nom du serveur de fichiers dans « Adresse » : il vérifie que le client le joint, à travers le réseau et les pare-feu entre les deux. Si l'administrateur du client a limité les destinations des contrôles de port (`port_targets` dans `agent.toml`), le serveur de fichiers doit figurer dans cette liste.

Sur les clients Linux, un partage monté est mesuré comme un disque local, à chaque contrôle, sur son point de montage. Un partage bloqué est ignoré pour ce tour au lieu de bloquer l'agent : un serveur qui ne répond plus se voit donc sur le contrôle de port, pas sur l'espace disque. Windows ignore les lecteurs réseau connectés.

## Mise en place

1. Ouvrez « Parc » et cliquez sur le serveur de fichiers.
2. Dans son onglet « Capteurs », choisissez « Ajouter un contrôle ».
3. Dans « Trouver un contrôle », tapez `nfs` ou `smb` et prenez « NFS répond » ou « Le partage de fichiers répond (SMB) ».
4. Laissez « Lever une alerte critique en cas d’échec » activé, choisissez « Ce serveur seulement » sous « Ajouter à », puis « Ajouter le contrôle ».
5. Ajoutez le service : cherchez `service`, prenez « Un service tourne » (ou « Un service Windows tourne ») et saisissez le nom de l'unité ou du service.
6. Sur chaque client qui monte le partage, ajoutez le même contrôle de port avec le nom du serveur de fichiers dans « Adresse ».

L'espace disque ne demande rien : il est déjà mesuré sur chaque serveur. 

## Modifier l'alerte

Dans l'onglet « Capteurs », ouvrez le menu de la ligne du contrôle et choisissez « Modifier ». Pour un port ou un service, « Alerte » bascule entre critique et avertissement et « Pendant au moins » fixe combien de minutes le problème doit durer. Pour l'espace d'un partage, réglez « Avertissement à » et « Critique à » en pourcentage. « Appliquer à » choisit ce seul point de montage, le serveur, ou tous les serveurs du site. Sur la page « Alertes et contrôles » d'un site, les mêmes réglages sont sous « Quand alerter », où la gravité s'appelle « Lever ».

## Où part l'alerte

Les alertes s'affichent aussitôt dans « Supervision › Incidents » et sur la page du serveur. Pour être prévenu, ajoutez un canal dans « Paramètres › Notifications » : e-mail, webhook, Slack, Teams ou Discord, pour tout, pour un client ou pour un site. Une alerte critique que personne ne prend en charge dans les 15 minutes est aussi transmise aux administrateurs les plus proches, ou aux personnes désignées sur la page « Astreinte ».

## Quand l'alerte se déclenche

Le message donne la métrique du contrôle, sa valeur, le serveur qui exécute le contrôle et son site :

```
Critical: port_2049_up is 0 on app-1 (paris)
Warning: disk_used_ratio /mnt/backup is 0.88 on app-1 (paris)
```

Depuis un client, le serveur nommé est le client, pas le serveur de fichiers. Par e-mail, l'objet reprend cette ligne après `[MonitorFlow]`, avec un lien vers l'alerte. « Prendre en charge » signale que vous vous en occupez. Vérifiez ensuite :

1. **Le serveur de fichiers :** est-il allumé, son service tourne-t-il ? `systemctl status nfs-server` ou `smbd`, `Get-Service LanmanServer` sous Windows.
2. **Le réseau, si seuls certains clients échouent :** depuis un client, `nc -zv <serveur de fichiers> 2049` (ou 445).
3. **L'espace :** `df -h <point de montage>` sur le client, puis ce qui a grossi sur le serveur de fichiers. Voir [Comment surveiller l'espace disque](surveiller-espace-disque.md).

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Collez ensuite sur chaque serveur la commande de « Paramètres › Ajouter des serveurs ». Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l'agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
