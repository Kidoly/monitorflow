---
title: "Comment surveiller Apache"
description: "Soyez alerté quand le serveur web Apache s’arrête ou que les ports 80 et 443 ne répondent plus, sous Debian, Ubuntu, RHEL et Rocky."
slug: surveiller-apache
lang: fr
translation: monitor-apache
---

# Comment surveiller Apache

Le serveur HTTP Apache fait encore tourner bien des sites, intranets et applications PHP. Quand il s’arrête, tous les sites du serveur s’arrêtent avec lui. MonitorFlow surveille le service Apache et ses ports, et vous prévient en une ou deux minutes.

## Pourquoi c’est important

Apache s’arrête pour des raisons banales : un module ou un hôte virtuel en erreur après une modification et un redémarrage, un certificat déplacé, tous ses processus bloqués derrière une application lente, un disque plein, une mise à jour de paquets. Un Apache arrêté ne fait pas de bruit : le premier signalement vient d’un utilisateur qui ne peut plus joindre le site.

## Ce que MonitorFlow vérifie

Cherchez « apache » dans le catalogue des contrôles :

| Entrée du catalogue | Ce qu’elle fait | Alerte par défaut |
| --- | --- | --- |
| « Apache actif » | Le service systemd est actif : `apache2` sous Debian et Ubuntu, `httpd` sous RHEL et Rocky. Métrique `service_apache2_active` ou `service_httpd_active`, 1 s’il est actif | Critique s’il s’arrête, pendant 1 minute |
| « Le serveur web répond (HTTP) » | Le port 80 accepte les connexions TCP. Métrique `port_80_up` | Critique en cas d’échec, pendant 1 minute |
| « Le serveur web répond (HTTPS) » | Le port 443 accepte les connexions TCP. Métrique `port_443_up` | Critique en cas d’échec, pendant 1 minute |

Un service absent compte comme arrêté, ce qui signale aussi un mauvais nom d’unité. Un contrôle de port ouvre seulement une connexion TCP : il prouve qu’Apache accepte les connexions, pas que les pages s’affichent ; pour cela, voir [Comment surveiller un site web en HTTPS](surveiller-site-web-https.md).

Pour voir venir les erreurs, ajoutez « Une ligne dans un fichier journal » sur `/var/log/apache2/error.log` ou `/var/log/httpd/error_log`, avec un motif comme `\[[a-z0-9_]*:(crit|alert|emerg)\]`. Par défaut, l’utilisateur de l’agent, `monitorflow`, ne peut pas lire ce dossier. Voir [Comment surveiller des fichiers journaux](surveiller-fichiers-journaux.md).

## Mise en place

Sur un serveur Linux, l’agent a peut-être déjà vu Apache : en haut de l’onglet « Capteurs » du serveur, « Contrôles recommandés » indique alors « Apache is running » et ajoute en un clic le contrôle du service, un contrôle de port par port écouté et un contrôle de site web sur `http://127.0.0.1/`, chacun avec son alerte. Un site servi seulement sous son nom peut répondre une autre page à cette adresse : remplacez ensuite l’adresse du contrôle de site web par celle du site. Sinon :

1. Ouvrez « Parc » et cliquez sur le serveur.
2. Dans l’onglet « Capteurs », choisissez « Ajouter un contrôle ».
3. Dans « Trouver un contrôle », tapez `apache` et choisissez « Apache actif ».
4. « Service » contient `apache2`. Sous RHEL, Rocky et les autres systèmes de la famille Red Hat, remplacez-le par `httpd`.
5. Laissez « Lever une alerte critique en cas d’échec » activé.
6. Sous « Ajouter à », choisissez « Ce serveur seulement », ou « Chaque serveur de » son site si tous ont le même système.
7. Cliquez sur « Ajouter le contrôle ».

Ajoutez les deux contrôles de port de la même façon. Un contrôle de port se connecte à `127.0.0.1` ; si Apache écoute ailleurs, indiquez cette adresse dans « Adresse ». Pour tout un site, ouvrez « Paramètres › Sites », cliquez sur « Alertes et contrôles » sous le site, puis sur « Ajouter un contrôle ».

## Modifier l’alerte

Dans l’onglet « Capteurs », ouvrez le menu de la ligne et choisissez « Modifier ». « Alerte » choisit critique ou avertissement, « Pendant au moins » le nombre de minutes que doit durer le problème (augmentez-le si une tâche nocturne redémarre Apache, ou `0` pour alerter dès la première mauvaise valeur), et « Appliquer à » ce serveur seul ou tous ceux du site. Pour un site, utilisez « Quand alerter » sur sa page « Alertes et contrôles ».

## Où part l’alerte

Chaque alerte s’affiche dans « Supervision › Incidents » et sur la page du serveur. Pour être prévenu, ajoutez un canal dans « Paramètres › Notifications » : e-mail, webhook, Slack, Teams ou Discord, pour tout, un client ou un site ; « Envoyer un test » le vérifie. Le même contrôle en échec sur plusieurs serveurs est envoyé en un seul message. Une alerte critique que personne ne prend en charge en 15 minutes est aussi transmise aux administrateurs les plus proches qui ont indiqué comment les joindre sur la page « Astreinte ».

## Quand l’alerte se déclenche

```
Critical: service_apache2_active apache2.service is 0 on web-2 (lyon)
Critical: port_80_up is 0 on web-2 (lyon)
```

Par e-mail, l’objet reprend cette ligne après `[MonitorFlow]`, et le corps renvoie vers l’alerte. Un message `Resolved:` suit la réparation. Cliquez sur « Prendre en charge », puis vérifiez :

1. **Pourquoi il s’est arrêté :** `systemctl status apache2` (ou `httpd`) et `journalctl -u apache2 -n 50`, ou l’onglet « Journaux » du serveur.
2. **La configuration :** `sudo apachectl configtest` indique le fichier et la ligne fautifs.
3. **Le journal d’erreurs :** `tail -n 50 /var/log/apache2/error.log`, ou `/var/log/httpd/error_log`.
4. **Disque et mémoire :** tous deux peuvent arrêter Apache ([espace disque](surveiller-espace-disque.md), [CPU et mémoire](surveiller-cpu-memoire.md)).

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Ouvrez ensuite « Paramètres › Ajouter des serveurs » dans l’interface web et collez la commande affichée sur chaque serveur. Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l’agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
