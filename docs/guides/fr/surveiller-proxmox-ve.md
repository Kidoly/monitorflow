---
title: "Comment surveiller Proxmox VE"
description: "Surveillez vos hôtes Proxmox VE : l’interface web sur le port 8006, le service de cluster, et l’espace disque, le CPU et la mémoire dont dépendent toutes les VM."
slug: surveiller-proxmox-ve
lang: fr
translation: monitor-proxmox-ve
---

# Comment surveiller Proxmox VE

Un hôte Proxmox VE héberge de nombreux conteneurs et machines virtuelles : s’il manque de disque ou de mémoire, ou perd son service de cluster, tous en pâtissent. MonitorFlow s’installe sur l’hôte comme sur tout serveur Linux, et surveille les services Proxmox en plus du disque, du CPU et de la mémoire.

## Pourquoi c’est important

Sur Proxmox, les problèmes partent de peu. Le stockage se remplit d’instantanés et de sauvegardes jusqu’à figer les VM en écriture. La mémoire est surallouée et le noyau tue des processus. `pve-cluster` s’arrête après une coupure réseau ou un disque racine plein, et la configuration du cluster passe en lecture seule : impossible de démarrer, arrêter ou migrer une VM. `pveproxy` s’arrête et l’interface web avec lui, au pire moment.

## Ce que MonitorFlow vérifie

Proxmox VE repose sur Debian : l’agent Linux s’installe sur l’hôte, qui apparaît dans le parc comme tout serveur. Cherchez « proxmox » dans le catalogue des contrôles :

| Entrée du catalogue | Ce qu’elle fait | Alerte par défaut |
| --- | --- | --- |
| « Interface web Proxmox active » | Le service systemd `pveproxy`, interface web et API, est actif. Métrique `service_pveproxy_active` | Critique s’il s’arrête, pendant 1 minute |
| « L’interface web Proxmox répond » | Le port 8006 accepte les connexions TCP. Métrique `port_8006_up` | Critique en cas d’échec, pendant 1 minute |
| « Service de cluster Proxmox actif » | `pve-cluster`, qui détient la configuration du cluster, est actif. Métrique `service_pve_cluster_active` | Critique s’il s’arrête, pendant 1 minute |

Intégré, sans rien à ajouter :

- **Espace disque** de chaque système de fichiers monté : avertissement quand il est plein à plus de 85 %, critique au-delà de 95 %, pendant 5 minutes. Un stockage qui n’est pas un système de fichiers monté, comme un pool LVM-thin, n’est pas mesuré. Voir [espace disque](surveiller-espace-disque.md).
- **Activité des disques :** avertissement quand un disque met plus de 200 ms en moyenne à répondre, pendant 10 minutes.
- **Mémoire :** avertissement sous 10 % disponible, critique sous 5 %, pendant 5 minutes. **CPU :** avertissement au-delà de 90 % pendant 10 minutes. Voir [CPU et mémoire](surveiller-cpu-memoire.md).
- **Hors ligne :** alerte critique quand l’hôte ne s’est pas signalé depuis 5 minutes. Voir [serveur hors ligne](alerte-serveur-hors-ligne.md).

D’autres services, comme `pvedaemon` ou `pvestatd`, se surveillent avec le contrôle générique « Un service tourne ».

## Mise en place

1. Installez l’agent sur chaque hôte : ouvrez « Paramètres › Ajouter des serveurs » et collez la commande dans le shell de l’hôte. Proxmox n’a pas `sudo` par défaut : en root, retirez le mot `sudo` de la commande.
2. Ouvrez « Parc » et cliquez sur l’hôte.
3. Dans l’onglet « Capteurs », choisissez « Ajouter un contrôle ».
4. Dans « Trouver un contrôle », tapez `proxmox` et choisissez « Service de cluster Proxmox actif ». « Service » contient `pve-cluster`.
5. Laissez « Lever une alerte critique en cas d’échec » coché.
6. Sous « Ajouter à », choisissez « Chaque serveur de » suivi du nom du site qui regroupe vos hôtes, ou « Ce serveur seulement ».
7. Cliquez sur « Ajouter le contrôle ».

Ajoutez de même les deux contrôles de l’interface web. Pour tous les hôtes d’un coup, ouvrez « Paramètres › Sites », cliquez sur « Alertes et contrôles » sous le site, puis sur « Ajouter un contrôle ».

## Instantanés avant les changements

MonitorFlow peut aussi prendre un instantané Proxmox de la VM ou du conteneur d’un serveur avant qu’une commande de remédiation par l’IA ou une campagne de mises à jour ne le change, pour pouvoir revenir en arrière. Cela passe par l’API de Proxmox, pas par l’agent, et c’est désactivé par défaut : activez-le dans la section `[proxmox]` du `server.toml` du serveur central, avec une entrée `[[proxmox.clusters]]` par cluster (l’adresse de l’API de n’importe quel nœud et un jeton d’API). Donnez au jeton `VM.Snapshot`, `VM.Snapshot.Rollback` et `VM.Audit` sur les VM et les conteneurs, et `Datastore.Audit` ; son secret va dans un fichier que seul le serveur central lit. [`server.example.toml`](https://github.com/Kidoly/monitorflow/blob/main/deploy/config/server.example.toml) liste tous les réglages (en anglais). Chaque serveur est associé à sa VM ou à son conteneur tout seul ; la ligne « Retour arrière » des « Détails » du serveur montre l’association et permet de la corriger.

## Modifier l’alerte

Dans l’onglet « Capteurs », ouvrez le menu de la ligne et choisissez « Modifier ». Pour un service, « Alerte » choisit critique ou avertissement ; pour le disque ou la mémoire, réglez « Avertissement à » et « Critique à » en pourcentage. « Pendant au moins » fixe combien de minutes le problème doit durer, et « Appliquer à » ce serveur seul ou tous ceux du site : un hôte dont le stockage est fait pour être plein peut ainsi avoir ses propres seuils. Pour un site, utilisez « Quand alerter » sur sa page « Alertes et contrôles ».

## Où part l’alerte

Chaque alerte s’affiche dans « Supervision › Incidents » et sur la page du serveur. Pour être prévenu, ajoutez un canal dans « Paramètres › Notifications » : e-mail, webhook, Slack, Teams ou Discord, pour tout, un client ou un site ; « Envoyer un test » le vérifie. Le même contrôle en échec sur plusieurs hôtes part en un seul message. Une alerte critique non acquittée en 15 minutes est aussi transmise aux administrateurs les plus proches qui ont indiqué comment les joindre sur la page « Astreinte ».

## Quand l’alerte se déclenche

```
Critical: service_pve_cluster_active pve-cluster.service is 0 on pve1 (paris)
Warning: disk_used_ratio / is 0.87 on pve1 (paris)
```

Les valeurs de disque et de mémoire sont des fractions : `0.87` signifie 87 %. Par e-mail, l’objet reprend cette ligne après `[MonitorFlow]`, avec un lien vers l’alerte. Cliquez sur « Prendre en charge », puis vérifiez :

1. **Le service :** `systemctl status pve-cluster` et `journalctl -u pve-cluster -n 50`, ou l’onglet « Journaux » de l’hôte.
2. **Le cluster :** `pvecm status` indique si le nœud a le quorum.
3. **Le disque racine :** un `/` plein arrête `pve-cluster` ; `df -h /` et `du -xsh /var/log /var/lib/vz` trouvent ce qui a grossi.
4. **L’interface web :** `systemctl restart pveproxy` une fois la cause réglée.

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Ouvrez ensuite « Paramètres › Ajouter des serveurs » dans l’interface web et collez la commande affichée sur chaque serveur. Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l’agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
