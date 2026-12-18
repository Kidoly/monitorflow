---
title: "Comment surveiller les erreurs des fichiers journaux sous Linux et Windows"
description: "Soyez alerté quand une erreur, un échec de connexion ou un motif choisi apparaît dans un fichier journal, et lisez les journaux système de vos serveurs au même endroit."
slug: surveiller-fichiers-journaux
lang: fr
translation: monitor-log-files
---

# Comment surveiller les erreurs des fichiers journaux sous Linux et Windows

La plupart des pannes laissent une trace écrite avant que quiconque les remarque, dans des fichiers que personne ne lit tant que rien n’est cassé. MonitorFlow compte les lignes qui comptent et vous alerte dès qu’il en apparaît une.

## Pourquoi c’est important

Une sauvegarde qui échoue chaque nuit, un module qui dépasse son délai une fois par heure, des erreurs d’E/S sur un disque près de lâcher : chacun laisse une ligne dans un fichier, et rien d’autre. Le jour où un utilisateur se plaint, le journal contient déjà des semaines d’avertissements.

## Ce que MonitorFlow vérifie

Le contrôle « Une ligne dans un fichier journal » compte, à chaque passage, les nouvelles lignes d’un fichier qui correspondent à un motif : un texte simple ou une expression régulière. Le catalogue des contrôles en propose des versions prêtes à l’emploi pour Linux :

| Entrée du catalogue | Fichier | Lignes contenant |
| --- | --- | --- |
| « Erreurs dans syslog » | `/var/log/syslog` | `error` |
| « Échecs de connexion SSH » | `/var/log/auth.log` | `Failed password` |
| « Processus tués faute de mémoire » | `/var/log/kern.log` | `Out of memory\|oom-kill` |
| « Erreurs critiques de nginx » | `/var/log/nginx/error.log` | `\[(crit\|alert\|emerg)\]` |

Sa métrique est le nombre de lignes trouvées depuis le passage précédent, nommée d’après le fichier : `log_syslog_matches` pour `/var/log/syslog`.

Comment il lit les fichiers :

- Seules les lignes écrites après le démarrage du contrôle sont comptées, jamais l’historique du fichier. Après un redémarrage ou une mise à jour de l’agent, il reprend là où il s’était arrêté.
- Il suit le fichier lors de la rotation des journaux, qu’il soit renommé ou tronqué.
- Sous Linux, il ne lit que les fichiers sous `/var/log`. Pour surveiller des fichiers ailleurs, l’administrateur du serveur indique les dossiers dans `log_dirs`, sous `[sensors]` dans `/etc/monitorflow/agent.toml`, puis redémarre l’agent. Sous Windows, la liste reste vide jusqu’à ce que quelqu’un la remplisse, par exemple avec `log_dirs = ['D:\Logs\MyApp']`, et donne au service de l’agent le droit de lire le dossier.
- L’agent tourne sous l’utilisateur `monitorflow`, qui ne peut pas lire au départ la plupart des fichiers de `/var/log`. Sous Debian et Ubuntu, `syslog`, `auth.log` et `kern.log` appartiennent au groupe `adm` : ajoutez-y l’utilisateur avec `sudo usermod -aG adm monitorflow`, puis `sudo systemctl restart monitorflow-agent`. L’agent peut alors lire tous les journaux de ce groupe. D’ici là, la ligne du contrôle reste sur « En attente d’une première valeur ».
- Seuls les nombres de lignes remontent au serveur central, pas les lignes elles-mêmes.

Par ailleurs, chaque serveur Linux envoie au serveur central les avertissements et erreurs de son journal systemd, sans rien configurer : lisez-les dans l’onglet « Journaux » du serveur. Pour les journaux d’événements Windows, voir [Comment surveiller le journal d’événements Windows](surveiller-journal-evenements-windows.md).

## Mise en place

1. Ouvrez « Parc », cliquez sur le serveur et restez sur son onglet « Capteurs ».
2. Choisissez « Ajouter un contrôle » et tapez `log` dans « Trouver un contrôle » pour les entrées toutes prêtes, ou `journal` pour « Une ligne dans un fichier journal », pour votre propre fichier.
3. Remplissez « Fichier journal », le chemin complet, et « Lignes contenant », le texte ou l’expression régulière à chercher, comme `ERROR|FATAL` ou `timeout after [0-9]+ ms`.
4. Laissez « Lever un avertissement en cas d’échec » activé.
5. Sous « Ajouter à », choisissez « Ce serveur seulement » ou « Chaque serveur de » suivi de son site, puis cliquez sur « Ajouter le contrôle ».

Pour tout un site, passez par « Paramètres › Sites », puis « Alertes et contrôles », et « Ajouter un contrôle ».

## Modifier l’alerte

Par défaut, une seule ligne correspondante lève aussitôt un **avertissement**. Dans l’onglet « Capteurs », ouvrez le menu de la ligne du contrôle et choisissez « Modifier » :

- « Alerte » : passez-la en critique, pour les lignes qui signifient une panne.
- « Pendant au moins » : un nombre de minutes. Chaque passage compte les lignes de son intervalle ; avec 5 minutes, l’alerte ne s’ouvre que si des lignes correspondantes arrivent pendant 5 minutes d’affilée, et une ligne isolée est ignorée.
- « Appliquer à » : ce serveur seulement, ou tous les serveurs du site.

L’alerte se résout d’elle-même au premier passage qui ne trouve aucune nouvelle ligne correspondante.

## Où part l’alerte

Les alertes s’affichent aussitôt dans « Supervision › Incidents » et sur la page du serveur. Pour être prévenu, ajoutez un canal dans « Paramètres › Notifications » : e-mail, webhook, Slack, Teams ou Discord, pour tout, pour un client ou pour un site. Une alerte critique que personne ne prend en charge dans les 15 minutes est aussi transmise aux administrateurs les plus proches, ou aux personnes désignées sur la page « Astreinte ».

## Quand l’alerte se déclenche

Le message indique combien de lignes ont correspondu lors du dernier passage, et sur quel serveur :

```
Warning: log_syslog_matches is 3 on web-1 (paris)
```

Cliquez sur « Prendre en charge » sur la page de l’alerte, puis lisez les lignes sur le serveur autour de cette heure : `grep -i error /var/log/syslog | tail -50`, ou `Select-String -Path D:\Logs\MyApp\app.log -Pattern ERROR | Select-Object -Last 50` sous Windows. Sous Linux, l’onglet « Journaux » montre souvent le même problème vu du journal systemd.

Si le contrôle se déclenche sur des lignes sans importance, resserrez le motif plutôt que de désactiver l’alerte : `error` correspond aussi à `0 errors`.

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Collez ensuite sur chaque serveur la commande de « Paramètres › Ajouter des serveurs ». Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l’agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
