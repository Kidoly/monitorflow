---
title: "Comment surveiller nginx"
description: "Soyez alerté quand nginx s’arrête, quand les ports 80 et 443 ne répondent plus ou quand son journal d’erreurs signale des erreurs critiques, sur chaque serveur Linux."
slug: surveiller-nginx
lang: fr
translation: monitor-nginx
---

# Comment surveiller nginx

nginx se trouve devant l’essentiel de ce qu’offre un serveur Linux : sites, API, proxys inverses. Quand il s’arrête, tout ce qui est derrière disparaît d’un coup. MonitorFlow surveille le service nginx, ses ports et son journal d’erreurs.

## Pourquoi c’est important

nginx plante rarement seul. Il s’arrête à cause de son environnement : une faute dans la configuration qui l’empêche de redémarrer, un certificat déplacé, un disque plein, une mise à jour de paquet. Vu de l’extérieur, c’est pareil : le site est inaccessible, et un visiteur le remarque en premier. Le journal d’erreurs l’annonçait souvent bien avant : lignes `[crit]` sur des fichiers que nginx ne peut pas ouvrir, `[emerg]` quand une configuration ne se charge pas.

## Ce que MonitorFlow vérifie

Cherchez « nginx » dans le catalogue des contrôles :

| Entrée du catalogue | Ce qu’elle fait | Alerte par défaut |
| --- | --- | --- |
| « nginx actif » | Le service systemd `nginx` est actif. Métrique `service_nginx_active`, 1 s’il est actif | Critique s’il s’arrête, pendant 1 minute |
| « Le serveur web répond (HTTP) » | Le port 80 accepte les connexions TCP. Métrique `port_80_up` | Critique en cas d’échec, pendant 1 minute |
| « Le serveur web répond (HTTPS) » | Le port 443 accepte les connexions TCP. Métrique `port_443_up` | Critique en cas d’échec, pendant 1 minute |
| « Erreurs critiques de nginx » | Compte les lignes de `/var/log/nginx/error.log` marquées `[crit]`, `[alert]` ou `[emerg]`. Métrique `log_error_matches` | Avertissement à chaque ligne trouvée, aussitôt |

Un service absent compte comme arrêté. Un contrôle de port ouvre seulement une connexion TCP : il prouve que nginx accepte les connexions, pas que les pages s’affichent ; pour cela, voir [Comment surveiller un site web en HTTPS](surveiller-site-web-https.md). Le contrôle du journal ne compte que les nouvelles lignes et suit la rotation du fichier.

## Mise en place

Sur un serveur Linux, l’agent a peut-être déjà vu nginx : en haut de l’onglet « Capteurs » du serveur, « Contrôles recommandés » indique alors « nginx is running » et ajoute en un clic le contrôle du service, un contrôle de port par port écouté et un contrôle de site web sur `http://127.0.0.1/`, chacun avec son alerte. Un site servi seulement sous son nom peut répondre une autre page à cette adresse : remplacez ensuite l’adresse du contrôle de site web par celle du site. Sinon :

1. Ouvrez « Parc » et cliquez sur le serveur.
2. Dans l’onglet « Capteurs », choisissez « Ajouter un contrôle ».
3. Dans « Trouver un contrôle », tapez `nginx` et choisissez « nginx actif ». Le champ « Service » contient `nginx`.
4. Laissez « Lever une alerte critique en cas d’échec » activé.
5. Sous « Ajouter à », choisissez « Ce serveur seulement » ou « Chaque serveur de » son site.
6. Cliquez sur « Ajouter le contrôle ».

Procédez de même pour les deux contrôles de port et « Erreurs critiques de nginx ». Un contrôle de port se connecte à `127.0.0.1` ; si nginx écoute ailleurs, indiquez l’adresse dans « Adresse ». Pour tout un site, ouvrez « Paramètres › Sites », cliquez sur « Alertes et contrôles » sous le site, puis sur « Ajouter un contrôle ».

**Si le contrôle du journal affiche « access denied ».** Sous Debian et Ubuntu, les journaux de nginx appartiennent au groupe `adm`, dont l’utilisateur de l’agent, `monitorflow`, ne fait pas partie. Lancez `sudo usermod -aG adm monitorflow`, puis `sudo systemctl restart monitorflow-agent`. Notez que le groupe `adm` peut aussi lire d’autres journaux de `/var/log`. L’agent retente le contrôle toutes les 5 minutes.

## Modifier l’alerte

Dans l’onglet « Capteurs », ouvrez le menu de la ligne et choisissez « Modifier ». « Alerte » choisit critique ou avertissement, « Pendant au moins » le nombre de minutes que doit durer le problème (`0` alerte dès la première mauvaise valeur), et « Appliquer à » ce serveur seul ou tous ceux du site. Pour un site, utilisez « Quand alerter » sur sa page « Alertes et contrôles ».

## Une seule alerte quand nginx s’arrête

Quand nginx s’arrête, ses ports et son site échouent aussi. MonitorFlow relie ces contrôles quand l’agent voit que c’est bien nginx qui écoute le port : seul l’incident du service s’ouvre, et il nomme les autres contrôles en échec, « port_80 and http fail with it ». Un port qui se ferme alors que nginx tourne garde sa propre alerte. Si un autre serveur web ou un proxy tourne sur la même machine, MonitorFlow ne devine pas et garde des incidents séparés.

Les liens sont dans l’onglet « Dépend de » du serveur, avec la mention « par MonitorFlow ». Choisissez « Retirer » dans le menu d’une ligne pour retrouver des alertes séparées.

## Où part l’alerte

Chaque alerte s’affiche dans « Supervision › Incidents » et sur la page du serveur. Pour être prévenu, ajoutez un canal dans « Paramètres › Notifications » : e-mail, webhook, Slack, Teams ou Discord, pour tout, un client ou un site ; « Envoyer un test » le vérifie. Si nginx tombe sur plusieurs serveurs à la fois, un seul message part. Une alerte critique que personne ne prend en charge dans les 15 minutes est aussi transmise aux administrateurs les plus proches qui ont indiqué comment les joindre sur la page « Astreinte ».

## Quand l’alerte se déclenche

```
Critical: service_nginx_active nginx.service is 0 on web-1 (paris); port_80 and port_443 fail with it
Critical: port_443_up is 0 on web-1 (paris)
Warning: log_error_matches is 3 on web-1 (paris)
```

Par e-mail, l’objet reprend cette ligne après `[MonitorFlow]`, avec un lien vers l’alerte. Un message `Resolved:` suit la résolution. Cliquez sur « Prendre en charge », puis vérifiez :

1. **Pourquoi il s’est arrêté :** `systemctl status nginx` et `journalctl -u nginx -n 50`, ou l’onglet « Journaux » du serveur.
2. **La configuration :** `sudo nginx -t` indique le fichier et la ligne fautifs.
3. **Le journal d’erreurs :** `tail -n 50 /var/log/nginx/error.log`.
4. **Disque et mémoire :** tous deux peuvent arrêter nginx ([espace disque](surveiller-espace-disque.md), [CPU et mémoire](surveiller-cpu-memoire.md)).

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Ouvrez ensuite « Paramètres › Ajouter des serveurs » dans l’interface web et collez la commande affichée sur chaque serveur. Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l’agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
